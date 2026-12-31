// No value the server takes makes an admin's table scroll sideways, at
// 1280 × 800, 1024 × 768, 834 × 1112 or 768 × 1024. Connections with a mix of ordinary targets (a VNC
// target with roles "administrators", a long dashed name and an EC2 host name) and one whose every
// column holds the longest value it takes (a 63-character name, a 200-character host, roles of 200
// characters), its own rows and the whole list; and Invitations with an invitation of a
// 200-character email, the longest name (128), and four roles of 63: each cell wraps, and neither
// the page nor the table's region scrolls sideways. The kind, the host trust's pill and the row's
// actions stay whole, and each row's menu is inside the table (at a tablet's width the quiet
// Duplicate goes: it is in the menu too). And ordinary values ("admi/n",
// "frank@example.te/st", "Withdra/w" at 768) break only between words or after a word's
// punctuation: only a word longer than words.ts's WHOLE breaks inside it. Connections with ordinary
// rows only (rows which scrolled 14 px at 1024
// and cut every row's ⋯ off between 830 and 880) fits at every width from 768 to 1280, and a one-row
// table's menu shows whole.

import { randomBytes } from 'node:crypto';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, idpSignIn, menuWhole, noSidewaysScroll, themed } from './app-helpers.ts';
import { laidOut } from './app-overflow-helpers.ts';
import { cleanUp } from './app-admin-helpers.ts';
import { env, salsaCli } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

// 1024 with the navigation open, and 834 (a tablet's), are where a table's rows outgrow its room
// above the 44rem that folds it (Connections scrolled 14 px at 1024 and 36 px at 850).
const SIZES = [
  { width: 1280, height: 800 },
  { width: 1024, height: 768 },
  { width: 834, height: 1112 },
  { width: 768, height: 1024 },
] as const;

/** Sets the window to `size` and waits until the page is laid out at it: the shell takes its
 * navigation's form from the width a moment after the resize (nav.ts: a `matchMedia` listener), and
 * until then a table measured at 768 still has the whole navigation beside it. */
async function resize(page: Page, size: { readonly width: number; readonly height: number }): Promise<void> {
  await page.setViewportSize(size);
  await expect(page.getByTestId('app-shell')).toHaveAttribute('data-layout', size.width >= 1024 ? 'wide' : size.width >= 640 ? 'narrow' : 'phone');
  await page.evaluate(laidOut);
}

/** `length` lowercase letters, with no space or dash to break at. Each digit of the seed becomes a
 * letter of its own (0 to 9: g to p), so that two seeds make two words: one letter for all ten made
 * every all-digit seed the same word, and two of a test's roles alike, which the server refuses. */
function word(length: number, seed = randomBytes(4).toString('hex')): string {
  return (seed + 'x'.repeat(length)).slice(0, length).replace(/[0-9]/g, (d) => String.fromCharCode(103 + Number(d)));
}

/** Neither the page nor the table's region scrolls sideways, and the region's right edge is in the
 * viewport. */
async function fits(page: Page, region: string): Promise<void> {
  await noSidewaysScroll(page);
  const box = await page.getByTestId(region).evaluate((e) => ({ scroll: e.scrollWidth, client: e.clientWidth, right: e.getBoundingClientRect().right }));
  expect(box.scroll, `${region} scrolls sideways`).toBeLessThanOrEqual(box.client);
  expect(box.right, `${region} runs past the window`).toBeLessThanOrEqual(page.viewportSize()?.width ?? 0);
}

/** A word longer than this may break inside it (web/app/src/ds/words.ts's WHOLE). */
const WHOLE = 16;

/** Each place in `table`'s rows where a line breaks inside a word of `WHOLE` characters or fewer: not
 * after a space or a word's punctuation. Each names its cell's text with a `|` where it breaks. */
async function brokenWords(page: Page, table: string): Promise<string[]> {
  return page.getByTestId(table).evaluate((e, whole) => {
    const bad: string[] = [];
    for (const cell of Array.from(e.querySelectorAll('tbody th, tbody td'))) {
      let text = '';
      let last: { parent: Element | null; bottom: number } | null = null;
      const breaks: number[] = [];
      const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode() as Text | null; node !== null; node = walker.nextNode() as Text | null) {
        for (let i = 0; i < node.length; i++) {
          const range = document.createRange();
          range.setStart(node, i);
          range.setEnd(node, i + 1);
          const rect = range.getClientRects()[0];
          if (rect !== undefined && rect.width > 0 && !/\s/.test(node.data[i] ?? '')) {
            // A character on a line below the last one's, in the same element: a line breaks before it.
            if (last !== null && last.parent === node.parentElement && rect.top >= last.bottom - 1) breaks.push(text.length);
            last = { parent: node.parentElement, bottom: rect.bottom };
          }
          text += node.data[i];
        }
      }
      for (const at of breaks) {
        if (/[\s@._\-:/+,;=&?#]/.test(text[at - 1] ?? ' ')) continue;
        const start = text.slice(0, at).search(/\S*$/);
        const end = at + (text.slice(at).search(/\s|$/));
        if (end - start <= whole) bad.push(`${text.slice(0, at)}|${text.slice(at)}`);
      }
    }
    return bad;
  }, WHOLE);
}

/** `whole` is on one line: well under 2.5 times its font's size high (two lines are over it). */
async function oneLine(whole: Locator): Promise<void> {
  const { height, font } = await whole.evaluate((e) => ({ height: e.getBoundingClientRect().height, font: parseFloat(getComputedStyle(e).fontSize) }));
  expect(height, `${await whole.textContent()} wraps`).toBeLessThan(2.5 * font);
}

/** Each row's menu button is inside the table's region, not cut off at its right edge. */
async function menusInside(page: Page): Promise<void> {
  const cut = await page.getByTestId('app-admin-table-region').evaluate((region) => {
    const right = region.getBoundingClientRect().right;
    return Array.from(region.querySelectorAll('button[data-testid^="app-admin-actions-"]'))
      .filter((b) => b.getBoundingClientRect().right > right)
      .map((b) => b.getAttribute('data-testid'));
  });
  expect(cut, "row menus cut off at the table's edge").toEqual([]);
}

let made: string[] = [];
test.afterEach(() => {
  cleanUp(env('SALSA_E2E_STATE'), made);
  made = [];
});

test("Connections fit ordinary and the longest values, its whole list too, at a tablet's width @app", async ({ browser }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  // Each name holds `mark`, so `?q=` shows this test's rows only: the shared server's list holds
  // other tests' targets too, which come and go.
  const mark = word(8);
  const ordinary = [
    { name: `${mark}-vnc-1`, args: ['--kind', 'vnc', '--host', '10.0.0.5', '--port', '5900', '--role', 'administrators'] },
    {
      name: `customer-portal-staging-database-${mark}`,
      args: ['--kind', 'vnc', '--host', 'ip-10-20-30-40.us-west-2.compute.internal', '--port', '5900', '--role', 'database-administrators', '--role', 'infrastructure-oncall'],
    },
    {
      name: `buildserver-prod-${mark}`,
      args: ['--kind', 'ssh', '--host', 'buildserver-prod.internal', '--port', '22', '--user', 'deploy', '--host-key', `SHA256:${randomBytes(32).toString('base64').replace(/=+$/, '')}`, '--role', 'administrators', '--role', 'developers'],
    },
  ];
  const name = word(63, mark);
  const host = word(200);
  const roles = [word(63), word(63), word(63)];
  const all = [...ordinary, { name, args: ['--kind', 'vnc', '--host', host, '--port', '5999', ...roles.flatMap((role) => ['--role', role])] }];
  for (const target of all) {
    made.push(target.name);
    const added = salsaCli(['target', 'add', target.name, ...target.args], state);
    expect(added.status, added.stderr).toBe(0);
  }

  const page = await themed(browser, 'light');
  await page.goto(appUrl(`admin/targets?q=${mark}`));
  for (const target of all) await expect(page.getByTestId(`app-admin-target-${target.name}`)).toBeVisible();
  for (const size of SIZES) {
    await resize(page, size);
    await expect(page.getByTestId('app-admin-table')).toContainText(host);
    await fits(page, 'app-admin-table-region');
    await menusInside(page);
    // What is short and whole stays on one line: the kind, the pill and the row's menu.
    for (const target of all) {
      await oneLine(page.getByTestId(`app-admin-trust-${target.name}`));
      await oneLine(page.getByTestId(`app-admin-actions-${target.name}`));
    }
    for (const kind of await page.locator('.admin-kind').all()) await oneLine(kind);
    expect(await brokenWords(page, 'app-admin-table'), `Connections at ${size.width}`).toEqual([]);
    // A row's actions are in one place at every width: its menu, with Duplicate in it.
    await expect(page.getByTestId(`app-admin-duplicate-${name}`)).toHaveCount(0);
    await page.getByTestId(`app-admin-actions-${name}`).click();
    await expect(page.getByTestId(`app-admin-copy-${name}`)).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByTestId(`app-admin-copy-${name}`)).toBeHidden();
  }

  // The whole list: these rows beside the server's own and what other tests have there meanwhile.
  await page.goto(appUrl('admin/targets'));
  for (const target of all) await expect(page.getByTestId(`app-admin-target-${target.name}`)).toBeVisible();
  for (const size of SIZES) {
    await resize(page, size);
    await fits(page, 'app-admin-table-region');
    await menusInside(page);
  }
  await page.context().close();
});

test("Connections with ordinary rows fit at every width from 768 to 1280, and a one-row table's menu is whole @app", async ({ browser }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  // Ordinary rows: at 1024 the table needed 14 px more
  // than its region had, and between 830 and 880 up to 36, every row's ⋯ cut off at its right edge,
  // because the table folded only under a fixed 44rem. Each name holds `mark` (see above).
  const mark = word(8);
  const ssh = (host: string) => ['--kind', 'ssh', '--host', host, '--port', '22', '--user', 'deploy', '--host-key', `SHA256:${randomBytes(32).toString('base64').replace(/=+$/, '')}`];
  const rows = [
    { name: `vnc-1-${mark}`, args: ['--kind', 'vnc', '--host', '10.0.0.5', '--port', '5900', '--role', 'administrators'] },
    { name: `buildserver-prod-${mark}`, args: [...ssh('buildserver-prod.internal'), '--role', 'administrators', '--role', 'developers'] },
    {
      name: `customer-portal-staging-database-${mark}`,
      args: ['--kind', 'vnc', '--host', 'ip-10-20-30-40.us-west-2.compute.internal', '--port', '5900', '--role', 'database-administrators', '--role', 'infrastructure-oncall'],
    },
    { name: `monitoringserver-${mark}`, args: ['--kind', 'vnc', '--host', 'databasereplicas.internal', '--port', '5900', '--role', 'applicationadmin', '--role', 'securityauditors'] },
    { name: `warehousemanager-${mark}`, args: [...ssh('warehousemanager'), '--role', 'warehouseoperator', '--role', 'infrastructures'] },
  ];
  for (const target of rows) {
    made.push(target.name);
    const added = salsaCli(['target', 'add', target.name, ...target.args], state);
    expect(added.status, added.stderr).toBe(0);
  }

  const page = await themed(browser, 'light');
  await page.goto(appUrl(`admin/targets?q=${mark}`));
  for (const target of rows) await expect(page.getByTestId(`app-admin-target-${target.name}`)).toBeVisible();
  // Every 8 px: the region never scrolls and each row's ⋯ is inside it.
  for (let width = 768; width <= 1280; width += 8) {
    await test.step(`at ${width} px`, async () => {
      await resize(page, { width, height: 900 });
      await fits(page, 'app-admin-table-region');
      await menusInside(page);
    });
  }

  // On a phone each row is a block: nothing is cut off at the view's edge, neither a row's last
  // pill nor its ⋯, and the list is a table still.
  await resize(page, { width: 390, height: 844 });
  await fits(page, 'app-admin-table-region');
  await menusInside(page);
  await expect(page.getByRole('table')).toHaveCount(1);
  for (const target of rows) {
    const pill = await page.getByTestId(`app-admin-trust-${target.name}`).boundingBox();
    expect(pill !== null && pill.x >= 0 && pill.x + pill.width <= 390, `${target.name}'s pill is whole at 390`).toBe(true);
  }

  // A table of one row: its menu's items show whole below it, at 1280, at a tablet's width and at 768.
  const one = rows[4]!.name;
  await page.goto(appUrl(`admin/targets?q=${one}`));
  await expect(page.getByTestId('app-admin-table').locator('tbody tr')).toHaveCount(1);
  for (const size of [SIZES[0], SIZES[2], SIZES[3]]) {
    await resize(page, size);
    await menuWhole(page, `app-admin-actions-${one}`, [`app-admin-edit-${one}`, `app-admin-copy-${one}`, `app-admin-delete-${one}`], `Connections at ${size.width}`);
  }
  await page.context().close();
});

test("an admin's tables wrap the longest invitation the server takes and never scroll sideways @app", async ({ browser }) => {
  test.setTimeout(60_000);
  // Invitations, on the login server: an email of 200 characters, a name of 128 (the most the
  // server takes), four roles of 63.
  const email = `${word(60)}@${word(63)}.${word(63)}.example.test`;
  const person = word(128);
  const theirs = [word(63), word(63), word(63), word(63)];
  const frank = await themed(browser, 'light');
  await frank.goto(appUrl('admin/users', loginUrl()));
  await frank.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(frank, 'frank@example.test');
  await frank.getByTestId('app-admin-users-invite').click();
  await frank.getByTestId('app-admin-invite-email').fill(email);
  await frank.getByTestId('app-admin-invite-name').fill(person);
  await frank.getByTestId('app-admin-invite-roles').fill(theirs.join(' '));
  await frank.getByTestId('app-admin-invite-submit').click();
  await expect(frank.getByTestId('app-admin-invite-link')).toBeFocused();
  await frank.getByTestId('app-admin-invite-done').click();
  await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toBeVisible();
  // The status line names the email: it wraps as well.
  await expect(frank.getByTestId('app-admin-users-status')).toHaveText(`Invited ${email}.`);
  for (const size of SIZES) {
    await resize(frank, size);
    await expect(frank.getByTestId('app-admin-invitations-table')).toContainText(person);
    await fits(frank, 'app-admin-invitations-table-region');
    await fits(frank, 'app-admin-users-table-region');
    await oneLine(frank.getByTestId(`app-admin-invitation-${email}-withdraw`));
    expect(await brokenWords(frank, 'app-admin-invitations-table')).toEqual([]);
  }
  // The shared login server keeps no invitation of this test's.
  // Its dialog names it, wrapped inside the dialog.
  await frank.getByTestId(`app-admin-invitation-${email}-withdraw`).click();
  const dialog = frank.getByTestId('app-admin-withdraw-dialog');
  await expect(dialog).toContainText(`Withdraw the invitation of ${email}?`);
  const box = await dialog.evaluate((e) => ({ scroll: e.scrollWidth, client: e.clientWidth }));
  expect(box.scroll, 'the dialog scrolls sideways').toBeLessThanOrEqual(box.client);
  await frank.getByTestId('app-admin-withdraw-confirm').click();
  await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toHaveCount(0);
  await frank.context().close();
});

test("an admin's tables break ordinary values only between words, at a tablet's width too @app", async ({ browser }) => {
  test.setTimeout(60_000);
  // Users (alice, bob, frank), an ordinary invitation and Roles, on the login server.
  const email = `dana-${randomBytes(3).toString('hex')}@example.test`;
  const frank = await themed(browser, 'light');
  await frank.goto(appUrl('admin/users', loginUrl()));
  await frank.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(frank, 'frank@example.test');
  await frank.getByTestId('app-admin-users-invite').click();
  await frank.getByTestId('app-admin-invite-email').fill(email);
  await frank.getByTestId('app-admin-invite-name').fill('Dana');
  await frank.getByTestId('app-admin-invite-roles').fill('ops');
  await frank.getByTestId('app-admin-invite-submit').click();
  await expect(frank.getByTestId('app-admin-invite-link')).toBeFocused();
  await frank.getByTestId('app-admin-invite-done').click();
  const withdraw = frank.getByTestId(`app-admin-invitation-${email}-withdraw`);
  await expect(withdraw).toBeVisible();
  for (const size of SIZES) {
    await resize(frank, size);
    await fits(frank, 'app-admin-users-table-region');
    await fits(frank, 'app-admin-invitations-table-region');
    expect(await brokenWords(frank, 'app-admin-users-table'), `Users at ${size.width}`).toEqual([]);
    expect(await brokenWords(frank, 'app-admin-invitations-table'), `Invitations at ${size.width}`).toEqual([]);
    await oneLine(withdraw);
  }
  // Roles: each role with its people and its connections.
  await frank.goto(appUrl('admin/roles', loginUrl()));
  await expect(frank.getByTestId('app-admin-roles-table')).toBeVisible();
  for (const size of SIZES) {
    await resize(frank, size);
    await fits(frank, 'app-admin-roles-table-region');
    expect(await brokenWords(frank, 'app-admin-roles-table'), `Roles at ${size.width}`).toEqual([]);
  }
  await frank.goto(appUrl('admin/users', loginUrl()));
  await withdraw.click();
  await frank.getByTestId('app-admin-withdraw-confirm').click();
  await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toHaveCount(0);
  await frank.context().close();
});
