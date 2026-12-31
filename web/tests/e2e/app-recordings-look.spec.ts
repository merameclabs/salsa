// Recordings and a recording, as they look at a laptop's 1280 × 800 and a tablet's
// 768 × 1024, in both themes. A recording is a row with its target beside its kind's icon, who,
// when, how long, and its state as a pill (on a phone, three short lines with nothing off the
// screen's side); none matching is an empty state with an icon; and a
// recording's page has its details in one line and its player's controls (Play, the position,
// the time, Speed, Download and Full screen) in one bar under its screen, on the screen at once. Nothing
// scrolls sideways, long names neither (the test's own list, `page.route`), and axe finds nothing.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, noSidewaysScroll, themed } from './app-helpers.ts';
import { laidOut } from './app-overflow-helpers.ts';
import { recordTerminal } from './app-recordings-helpers.ts';

const SIZES = [
  { width: 1280, height: 800 },
  { width: 768, height: 1024 },
] as const;
const THEMES: readonly Theme[] = ['light', 'dark'];

/** Rows with long names: a target with hyphens, one of
 * 63 letters with no break, people's emails and an agent run's name; each kind and state. */
function longRows(): unknown[] {
  const started = new Date().toISOString();
  return [
    { id: 's-look-1', kind: 'terminal', target: 'customer-portal-staging-database', who: 'alice.longname@example.test', principal: 'u1', started_at: started, duration_ms: 3_723_000, state: 'complete' },
    { id: 's-look-2', kind: 'desktop', target: 'buildserver-prod', who: 'infrastructure-oncall@example.test', principal: 'u2', started_at: started, duration_ms: 61_000, state: 'incomplete' },
    { id: 's-look-3', kind: 'agent', target: 'dev-ssh', who: 'Agent run ru-0123456789abcdef', principal: 'u3', started_at: started, duration_ms: 5_000, state: 'live' },
    { id: 's-look-4', kind: 'terminal', target: 'abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijk', who: 'bob@example.test', principal: 'u4', started_at: started, duration_ms: 5_000, state: 'complete' },
  ];
}

/** The window at `size`, once the shell has that width's layout. */
async function resize(page: Page, size: (typeof SIZES)[number]): Promise<void> {
  await page.setViewportSize(size);
  await expect(page.getByTestId('app-shell')).toHaveAttribute('data-layout', size.width >= 1024 ? 'wide' : 'narrow');
  await page.evaluate(laidOut);
}

test('Recordings and a recording at 1280 × 800 and 768 × 1024, in both themes: rows with their kind, a player with its controls in one bar @app', async ({ browser, page }) => {
  test.setTimeout(180_000);
  const { id } = await recordTerminal(page);
  const found: string[] = [];
  const axe = async (p: Page, what: string) => {
    for (const v of await axeViolations(p)) found.push(`${what}: ${v}`);
  };

  for (const theme of THEMES) {
    const p = await themed(browser, theme);
    for (const size of SIZES) {
      const at = `${size.width} × ${size.height}, ${theme}`;
      // The list: the header says whose recordings these are; the row has its kind's icon beside its
      // target, who, when, how long, and its state as a pill.
      await p.goto(appUrl('recordings?target=dev-ssh'));
      await resize(p, size);
      await expect(p.getByTestId('app-recordings-scope')).toHaveText('Every recording in Salsa.');
      const row = p.getByRole('row').filter({ has: p.getByTestId(`salsa-recording-${id}`) });
      await expect(row).toBeVisible();
      // The page's heading says Recordings: the list's caption is a screen reader's alone.
      await expect(p.locator('caption')).toHaveText('Recordings');
      expect((await p.locator('caption').boundingBox())!.width, `${at}: the caption is unseen`).toBeLessThanOrEqual(1);
      await expect(p.getByTestId(`salsa-recording-${id}`).locator('time')).toHaveAttribute('datetime', /^\d{4}-/);
      const target = row.locator('[part="target"]');
      await expect(target).toHaveText('dev-ssh');
      await expect(target.locator('svg')).toBeVisible();
      await expect(row.getByTestId('salsa-recordings-who')).toHaveText('dev');
      await expect(row).toContainText('Terminal');
      await expect(row.getByRole('cell').nth(3)).toHaveText(/^\d+:\d\d$/);
      const state = row.locator('[part="state"]');
      await expect(state).toHaveText('Complete');
      await expect(state).toHaveAttribute('data-tone', 'success');
      // Each of the row's pieces on one line, the icon beside the name.
      const icon = await target.locator('svg').boundingBox();
      const name = await target.boundingBox();
      expect(icon!.height, `${at}: the icon is the text's size`).toBeLessThan(24);
      expect(Math.abs(icon!.y + icon!.height / 2 - (name!.y + name!.height / 2)), `${at}: the icon beside the target`).toBeLessThan(3);
      const table = await p.getByTestId('salsa-recordings-table').evaluate((e) => {
        const region = e.parentElement!;
        return { scroll: region.scrollWidth, client: region.clientWidth };
      });
      expect(table.scroll, `${at}: the table scrolls sideways`).toBeLessThanOrEqual(table.client);
      await noSidewaysScroll(p);
      await axe(p, `Recordings (${at})`);

      // Long names wrap: the table still fits, each row's state inside it.
      const list = (url: URL) => url.pathname === '/api/v1/recordings';
      await p.route(list, (route) => route.fulfill({ json: { items: longRows(), next_cursor: null } }));
      await p.goto(appUrl('recordings?target=look-long'));
      await expect(p.getByTestId('salsa-recording-s-look-4')).toBeVisible();
      await p.evaluate(laidOut);
      const long = await p.getByTestId('salsa-recordings-table').evaluate((e) => {
        const region = e.parentElement!;
        const right = region.getBoundingClientRect().right;
        return { scroll: region.scrollWidth, client: region.clientWidth, past: [...e.querySelectorAll('[part="state"]')].filter((s) => s.getBoundingClientRect().right > right).length };
      });
      expect(long.scroll, `${at}: long names scroll the table sideways`).toBeLessThanOrEqual(long.client);
      expect(long.past, `${at}: a state past the table's edge`).toBe(0);
      await noSidewaysScroll(p);
      await p.unroute(list);

      // None matching: the empty state, with its icon.
      await p.goto(appUrl('recordings?target=no-such-target-look'));
      const empty = p.getByTestId('salsa-recordings-empty');
      await expect(empty).toHaveText('No recordings match.');
      await expect(empty.locator('svg')).toBeVisible();
      await axe(p, `Recordings, none matching (${at})`);

      // None at all, with nothing narrowing the list: it says so, not that a search found nothing.
      await p.route(list, (route) => route.fulfill({ json: { items: [], next_cursor: null } }));
      await p.goto(appUrl('recordings'));
      await expect(p.getByTestId('salsa-recordings-empty')).toHaveText('No recordings yet');
      await p.unroute(list);

      // A recording: its details in one line, the kind with its icon and the state a pill; then the
      // player, its controls in one bar under the screen, all of it on the screen without scrolling.
      await p.goto(appUrl(`recordings/${id}`));
      await expect(p.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
      await p.evaluate(laidOut);
      const details = p.getByTestId('app-recording-details');
      expect((await details.boundingBox())!.height, `${at}: the details are one line`).toBeLessThan(40);
      await expect(details).toContainText('dev-ssh');
      await expect(details.locator('dd', { hasText: 'Terminal' }).locator('svg')).toBeVisible();
      await expect(details.locator('.ds-pill')).toHaveText('Complete');
      await expect(details.locator('.ds-pill')).toHaveAttribute('data-tone', 'success');
      const bar = await p.getByTestId('app-player-controls').boundingBox();
      const screen = await p.getByTestId('app-player-element').boundingBox();
      expect(bar!.y, `${at}: the bar is under the screen`).toBeGreaterThanOrEqual(screen!.y + screen!.height - 1);
      expect(bar!.y + bar!.height, `${at}: the bar shows without scrolling`).toBeLessThanOrEqual(size.height);
      const centres: number[] = [];
      for (const control of ['app-player-toggle', 'app-player-seek', 'app-player-time', 'app-player-speed', 'app-player-download', 'app-player-fullscreen']) {
        const box = (await p.getByTestId(control).boundingBox())!;
        expect(box.y, `${at}: ${control} is in the bar`).toBeGreaterThanOrEqual(bar!.y);
        expect(box.y + box.height, `${at}: ${control} is in the bar`).toBeLessThanOrEqual(bar!.y + bar!.height);
        centres.push(box.y + box.height / 2);
      }
      expect(Math.max(...centres) - Math.min(...centres), `${at}: the controls stand on one line`).toBeLessThan(3);
      await noSidewaysScroll(p);
      await axe(p, `a recording (${at})`);

      // Playing, Play is Pause, in the same place.
      const toggle = p.getByTestId('app-player-toggle');
      const before = (await toggle.boundingBox())!;
      await expect(toggle).toHaveAccessibleName('Play');
      await expect(toggle.locator('svg')).toBeVisible();
      await toggle.click();
      await expect(toggle).toHaveAccessibleName(/^(Pause|Play)$/);
      await expect(p.getByTestId('app-player-state')).toHaveText(/^(Playing|Ended)$/);
      const after = (await toggle.boundingBox())!;
      expect(Math.abs(after.y - before.y), `${at}: Pause stands where Play stood`).toBeLessThan(1);
    }
    await p.context().close();
  }
  expect(found).toEqual([]);
});

test("on a phone a recording is three short lines: nothing is off the screen's side, long names neither, and it is still a table's row @app", async ({ browser }) => {
  const found: string[] = [];
  for (const theme of THEMES) {
    const p = await themed(browser, theme);
    await p.setViewportSize({ width: 390, height: 844 });
    await p.route((url: URL) => url.pathname === '/api/v1/recordings', (route) => route.fulfill({ json: { items: longRows(), next_cursor: null } }));
    await p.goto(appUrl('recordings'));
    await expect(p.getByTestId('salsa-recording-s-look-4')).toBeVisible();
    await p.evaluate(laidOut);
    const seen = await p.getByTestId('salsa-recordings-table').evaluate((e) => {
      const region = e.parentElement!;
      const box = region.getBoundingClientRect();
      const inside = (el: Element) => {
        const r = el.getBoundingClientRect();
        return r.width > 1 && r.left >= box.left - 1 && r.right <= box.right + 1;
      };
      return {
        scroll: region.scrollWidth,
        client: region.clientWidth,
        states: [...e.querySelectorAll('[part="state"]')].filter(inside).length,
        times: [...e.querySelectorAll('time')].filter(inside).length,
        whos: [...e.querySelectorAll('[part="who"]')].filter(inside).length,
        head: e.querySelector('thead')!.getBoundingClientRect().width,
        rows: [...e.querySelectorAll('tbody tr')].map((tr) => Math.round(tr.getBoundingClientRect().height)),
      };
    });
    expect(seen.scroll, `${theme}: the list scrolls sideways`).toBeLessThanOrEqual(seen.client);
    expect([seen.states, seen.times, seen.whos], `${theme}: every state, time and name on the screen`).toEqual([4, 4, 4]);
    expect(seen.head, `${theme}: the columns' heads are unseen`).toBeLessThanOrEqual(1);
    for (const height of seen.rows) expect(height, `${theme}: a recording is a few lines`).toBeLessThan(200);
    // Still a table to a screen reader: its rows and their cells, under the heads.
    await expect(p.getByRole('row')).toHaveCount(5);
    await expect(p.getByRole('columnheader')).toHaveCount(6);
    await expect(p.getByRole('row').nth(1).getByRole('cell')).toHaveCount(5);
    await noSidewaysScroll(p);
    for (const v of await axeViolations(p)) found.push(`Recordings on a phone (${theme}): ${v}`);
    await p.context().close();
  }
  expect(found).toEqual([]);
});
